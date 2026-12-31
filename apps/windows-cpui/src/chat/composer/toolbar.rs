fn action_width(
    voice_width: f32,
    cancel: bool,
    running: bool,
    show_send: bool,
    steer: bool,
) -> f32 {
    // Voice and the send options are 28-pixel small buttons, stop and
    // send are 32; each after the first follows a 6-pixel gap.
    voice_width
        + if cancel { 32. } else { 0. }
        + if running { 38. } else { 0. }
        + if show_send {
            38. + if steer { 34. } else { 0. }
        } else {
            0.
        }
}

use super::{
    ComposerFrame, Conversation, ThreadStatus, Ui, assets, composer_style, pick_attachment_files,
};
impl Conversation {
    pub(super) fn composer_toolbar(
        &mut self,
        ui: &mut Ui<'_>,
        frame: &mut ComposerFrame,
        has_content: bool,
        side_command: bool,
    ) {
        let can_steer = self.can_steer();
        let running = self.composer_running();
        if !running {
            self.product.composer.stopping = None;
        }
        let stopping = running && self.stopping();
        // Once the agent has answered, the next message is what the composer waits for.
        let show_send = !crate::work_projection::at_work(self.product.thread.as_ref())
            || has_content
            || self.product.pending_sends.contains(&frame.selected);
        let chip = self.model_chip_text(&frame.selected);
        let available = ui.available_width() - 24.;
        #[cfg(windows)]
        let voice_status = available >= 600.;
        #[cfg(windows)]
        let voice_width = self.voice_width(ui, voice_status);
        #[cfg(not(windows))]
        let voice_width = 28.;
        let action_buttons = action_width(
            voice_width,
            frame.can_cancel,
            running,
            show_send,
            can_steer && !side_command,
        );
        let chip_width = chip.as_ref().map_or(0., |chip| {
            self.model_width(ui, chip, available, action_buttons, frame.switching)
        });
        // Reserve the attachment button and the gap before the trailing controls.
        let left = available - chip_width - action_buttons - 6.;
        let stacked = left < 28.;
        let toolbar = if stacked { ui.column() } else { ui.row() };
        toolbar
            .w_fill()
            .px(12)
            .pt(4)
            .pb(10)
            .gap(6)
            .items_end()
            .children(|ui| {
                // Keep the model beside the attachment controls when actions need their own line.
                ui.row().w_fill().gap(6).pb(2).items_end().children(|ui| {
                    let room = if stacked {
                        available - chip_width
                    } else {
                        left
                    };
                    // A child that its parent leads takes words alone, and keeps its settings.
                    if !self.guided_child() {
                        self.add_controls(ui, frame, room);
                    }
                    if let Some(chip) = &chip {
                        self.model_chip(ui, chip, chip_width - 6.);
                    }
                });
                ui.row().gap(6).items_center().children(|ui| {
                    if frame.can_cancel {
                        self.cancel_switch_button(ui, frame);
                    }
                    #[cfg(windows)]
                    ui.with_theme(composer_style::controls(ui), |ui| {
                        self.voice_controls(ui, frame.can_send, voice_status)
                    });
                    if stopping {
                        let label = if assets::current_language().starts_with("zh") {
                            "正在停止…"
                        } else {
                            "Stopping…"
                        };
                        composer_style::busy(ui, label);
                        if let Some(stop) = &self.product.composer.stopping
                            && !self.product.pending.contains_key(&stop.request)
                        {
                            ui.request_repaint_after(
                                super::STOP_GRACE.saturating_sub(stop.started.elapsed()),
                            );
                        }
                    } else if running {
                        frame.stop = composer_style::send(
                            ui,
                            assets::t("composer.stop"),
                            self.product.connected,
                            true,
                        );
                    }
                    self.send_controls(ui, frame, can_steer, has_content, side_command, show_send);
                });
            });
    }

    fn composer_running(&self) -> bool {
        self.product.thread.as_ref().is_some_and(|t| {
            t.status == ThreadStatus::Running || t.status == ThreadStatus::AwaitingInput
        })
    }

    fn model_width(
        &self,
        ui: &mut Ui<'_>,
        chip: &super::super::ModelChip,
        available: f32,
        actions: f32,
        switching: bool,
    ) -> f32 {
        chip.width(ui, self.model_space(available, actions, switching)) + 6.
    }
    fn model_space(&self, available: f32, action_buttons: f32, switching: bool) -> f32 {
        let free = available - action_buttons - 12.;
        let mut room = (available * 0.42).min(free - 28.).clamp(96., 240.);
        // Keep add, access and planning on one line before expanding the model.
        let spare = free - (2. * 30. + composer_style::COMPACT_PLAN);
        if !switching && spare < room && composer_style::plan(&self.product.options).is_some() {
            room = room.min(spare.floor().max(96.));
        }
        room
    }

    fn add_controls(&mut self, ui: &mut Ui<'_>, frame: &mut ComposerFrame, available: f32) {
        ui.row()
            .w_fill()
            .gap_x(2)
            .gap_y(4)
            .flex_wrap()
            .items_center()
            .children(|ui| {
                // The estimate holds the line before the first layout;
                // after it, the row's own width is exact.
                let available = available.min(ui.available_width());
                let theme = ui.theme();
                let ink = theme.muted_foreground.mix(theme.foreground, 0.3);
                let plus = assets::icon_color_at(ui, "plus", false, ink, 16.);
                let mut round = composer_style::controls(ui);
                round.radius = 14.;
                round.muted = theme.foreground.alpha(0.07);
                let add = ui.with_theme(round, |ui| {
                    ui.row()
                        .rounded(14)
                        .bg(theme.foreground.alpha(0.045))
                        .children(|ui| {
                            ui.button(assets::t("composer.add"))
                                .icon(&plus)
                                .icon_size(16.)
                                .icon_only()
                                .small()
                                .ghost()
                                .tooltip(assets::t("composer.add"))
                                .response()
                        })
                });
                let mut space = available - 30.;
                let workflow = !frame.switching && self.workflow_entry_available();
                let in_menu = space < 220. * theme.text_scale;
                ui.dropdown_menu(&add).side(cpui::Side::Top).children(|ui| {
                    self.attachment_menu(ui, frame);
                    if workflow && in_menu && self.product.connected {
                        for (key, team) in [("team.hub", true), ("workflow.templates", false)] {
                            ui.submenu(assets::t(key))
                                .children(|ui| self.workflow_menu(ui, team));
                        }
                    }
                });
                if workflow && !in_menu {
                    let compact = !self.selected.is_empty() || space < 425. * theme.text_scale;
                    for team in [true, false] {
                        ui.key(("workflow-launch", team), |ui| {
                            self.new_workflow_button(ui, compact, team)
                        });
                    }
                    space -= if compact { 64. } else { 188. };
                }
                if !frame.switching || self.native_dario_selection(&frame.selected) {
                    self.option_controls(ui, space.max(28.));
                }
            });
    }
    fn attachment_menu(&mut self, ui: &mut Ui<'_>, frame: &mut ComposerFrame) {
        let icon = assets::icon(ui, "image", false);
        if ui
            .menu_item(assets::t("composer.attach"))
            .icon(&icon)
            .clicked()
        {
            pick_attachment_files(ui, &frame.selected);
        }
        let paste = match (
            cfg!(windows),
            assets::language(&self.product.prefs).starts_with("zh"),
        ) {
            (true, true) => "粘贴文件或图片",
            (true, false) => "Paste files or image",
            (false, true) => "粘贴图片",
            (false, false) => "Paste image",
        };
        let clipboard = assets::icon(ui, "clipboard", false);
        if ui.menu_item(paste).icon(&clipboard).clicked() {
            if let Some(image) = ui.clipboard_image() {
                self.paste_attachment(&image, frame);
            } else {
                #[cfg(windows)]
                let handled = frame
                    .composer_input
                    .is_some_and(|input| self.paste_files(ui, &input, frame));
                #[cfg(not(windows))]
                let handled = false;
                if !handled {
                    self.report(assets::t("native.imageUnavailable").to_owned());
                }
            }
        }
        let cwd = self
            .product
            .thread
            .as_ref()
            .and_then(|thread| thread.cwd.as_deref())
            .unwrap_or(&self.product.cwd);
        let file = assets::icon(ui, "file", false);
        let terminal = assets::icon(ui, "square-terminal", false);
        let calls = self.can_call_agents();
        let mention = (calls || !cwd.is_empty())
            && ui
                .menu_item(assets::t(if calls {
                    "composer.mention"
                } else {
                    "composer.mentionFile"
                }))
                .icon(&file)
                .clicked();
        let command = !self.product.commands.is_empty()
            && ui
                .menu_item(assets::t("composer.slashCommand"))
                .icon(&terminal)
                .clicked();
        if mention || command {
            let token = if mention { "@" } else { "/" };
            if let Some(input) = frame.composer_input {
                let range = ui
                    .text_selection(&input)
                    .map(|selection| selection.range())
                    .unwrap_or(frame.draft.len()..frame.draft.len());
                ui.replace_text(&input, range, token);
            } else {
                frame.draft.push_str(token);
                frame.draft_changed = true;
            }
            self.product.composer.request_focus = true;
        }
    }
    fn cancel_switch_button(&mut self, ui: &mut Ui<'_>, frame: &mut ComposerFrame) {
        let label = if assets::language(&self.product.prefs).starts_with("zh") {
            "取消切换"
        } else {
            "Cancel switch"
        };
        let x = assets::icon_color_at(ui, "x", false, ui.theme().muted_foreground, 13.);
        if ui
            .button(label)
            .icon(&x)
            .icon_size(13.)
            .icon_only()
            .ghost()
            .small()
            .tooltip(label)
            .clicked()
        {
            self.cancel_switch(&frame.selected);
            frame.send = false;
        }
    }
    fn send_controls(
        &mut self,
        ui: &mut Ui<'_>,
        frame: &mut ComposerFrame,
        can_steer: bool,
        has_content: bool,
        side_command: bool,
        show_send: bool,
    ) {
        let mode = self.default_send_mode();
        let label = assets::t(if side_command {
            "side.ask"
        } else if self.composer_running() && mode == "queue" {
            "composer.queue"
        } else if can_steer {
            "composer.steer"
        } else {
            "composer.send"
        });
        if frame.creating {
            composer_style::busy(ui, assets::t("worktree.creating"));
        } else if show_send && !side_command && self.product.pending_sends.contains(&frame.selected)
        {
            composer_style::busy(ui, &format!("{label}…"));
        } else if show_send
            && composer_style::send(
                ui,
                label,
                (frame.can_send || side_command) && has_content,
                false,
            )
        {
            frame.send = true;
        }
        if show_send
            && can_steer
            && !side_command
            && !self.guided_child()
            && let Some(mode) = Self::send_options(ui, mode, frame.can_send && has_content)
        {
            frame.send = true;
            frame.send_mode = Some(mode.into());
        }
    }

    pub(crate) fn send_options(
        ui: &mut Ui<'_>,
        default: &str,
        enabled: bool,
    ) -> Option<&'static str> {
        Self::running_options(ui, default, enabled, true, None)
    }

    pub(crate) fn running_options(
        ui: &mut Ui<'_>,
        default: &str,
        enabled: bool,
        steer: bool,
        interrupt: Option<bool>,
    ) -> Option<&'static str> {
        let mut selected = None;
        let icon = assets::icon(ui, "chevron-down", false);
        let trigger = ui
            .button(assets::t("composer.sendOptions"))
            .icon(&icon)
            .icon_only()
            .ghost()
            .small()
            .tooltip(assets::t("composer.sendOptions"))
            .disabled(!enabled)
            .response();
        ui.dropdown_menu(&trigger)
            .side(cpui::Side::Top)
            .align(cpui::Align::End)
            .children(|ui| {
                for mode in ["queue", "steer"] {
                    if mode == "steer" && !steer {
                        continue;
                    }
                    if ui
                        .menu_item(assets::t(if mode == "queue" {
                            "composer.queue"
                        } else {
                            "composer.steer"
                        }))
                        .checked(mode == default)
                        .disabled(!enabled)
                        .clicked()
                    {
                        selected = Some(mode);
                    }
                }
                if let Some(allowed) = interrupt {
                    ui.menu_separator();
                    if ui
                        .menu_item(assets::t("workflow.interruptSend"))
                        .disabled(!enabled || !allowed)
                        .clicked()
                    {
                        selected = Some("interrupt");
                    }
                }
            });
        selected
    }
}
